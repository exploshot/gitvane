use gitvane_gpui::element_ids::{
    AGENT_ACCESS_SETTINGS_ID_NOT_ALLOWED, REPO_SETTINGS_PANEL_SELECTOR,
    SETTINGS_PAGE_HEADER_SELECTOR, SETTINGS_PAGE_SELECTOR, SETTINGS_TREE_SELECTOR,
    SETTINGS_VIEW_SELECTOR, repo_settings_tab_id,
};
use gitvane_gpui::model::{RepositorySettingsTab, RepositorySurface, SettingsDestination};
use gpui::{
    Bounds, Pixels, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext, point, px, size,
};
use tokio::runtime::Runtime;

use crate::repository_mount::{commit_files, init_repository, mount, wait_until};
use crate::support::{bounds, redraw};

const WIDTH_PX: f32 = 1400.0;
const HEIGHT_PX: f32 = 480.0;
const WHEEL_PX: f32 = -2000.0;
const WHEEL_INSET_PX: f32 = 20.0;

fn scroll_to_end(window: &mut VisualTestContext, page: Bounds<Pixels>) {
    window.simulate_event(ScrollEvent {
        position: point(page.center().x, page.top() + px(WHEEL_INSET_PX)),
        delta: ScrollDelta::Pixels(point(px(0.0), px(WHEEL_PX))),
        ..ScrollEvent::default()
    });
    redraw(window);
}

#[test]
fn only_the_settings_page_scrolls_under_a_fixed_header_and_tab_list() {
    let root = tempfile::tempdir().expect("directory");
    let base = root.path().canonicalize().expect("canonical root");
    let repository = init_repository(&base);
    commit_files(&repository, &[("alpha.txt".to_owned(), "one\n".to_owned())], "tracked");
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let (shell, dashboard, window) = mount(&mut cx, &tokio, &base);
    window.simulate_resize(size(px(WIDTH_PX), px(HEIGHT_PX)));
    dashboard.update(window, |dashboard, cx| dashboard.open_path(repository, cx));
    wait_until(window, "settings never opened", |window| {
        if let Some(view) = shell.read_with(window, |shell, _| shell.repository_view().cloned()) {
            view.update(window, |view, cx| view.open_surface(RepositorySurface::Settings, cx));
        }
        redraw(window);
        bounds(window, REPO_SETTINGS_PANEL_SELECTOR.to_owned()).is_some()
    });
    let agents = repo_settings_tab_id(RepositorySettingsTab::Agents.slug()).to_string();
    crate::click_support::click(window, agents.clone());
    let choice = AGENT_ACCESS_SETTINGS_ID_NOT_ALLOWED.to_owned();
    wait_until(window, "agent choices never appeared", |window| {
        redraw(window);
        bounds(window, choice.clone()).is_some()
    });
    let before = bounds(window, choice.clone()).expect("agent choice");
    let tab = bounds(window, agents.clone()).expect("agents tab");
    let page = bounds(window, SETTINGS_PAGE_SELECTOR.to_owned()).expect("page");
    let title = bounds(window, SETTINGS_PAGE_HEADER_SELECTOR.to_owned()).expect("title");
    let panel = bounds(window, REPO_SETTINGS_PANEL_SELECTOR.to_owned()).expect("panel");
    assert!(panel.bottom() <= px(HEIGHT_PX), "the modal grew past the window: {panel:?}");
    assert!(title.top() > panel.top(), "no shell header above the title: {title:?}");
    assert!(page.top() >= title.bottom(), "the title is inside the content: {page:?}");
    scroll_to_end(window, page);
    let after = bounds(window, choice).expect("agent choice");
    assert!(after.top() < before.top(), "the content did not overflow and scroll: {after:?}");
    wait_until(window, "the end of the page never came above the end of the panel", |window| {
        scroll_to_end(window, page);
        bounds(window, SETTINGS_PAGE_SELECTOR.to_owned())
            .is_some_and(|content| content.bottom() <= panel.bottom())
    });
    assert_eq!(
        bounds(window, agents),
        Some(tab),
        "the header and tab list scrolled with the content"
    );
    assert_eq!(bounds(window, SETTINGS_PAGE_HEADER_SELECTOR.to_owned()), Some(title));
    assert_eq!(bounds(window, REPO_SETTINGS_PANEL_SELECTOR.to_owned()), Some(panel));
}

#[test]
fn only_the_application_settings_page_scrolls() {
    let root = tempfile::tempdir().expect("directory");
    let base = root.path().canonicalize().expect("canonical root");
    let repository = init_repository(&base);
    commit_files(&repository, &[("alpha.txt".to_owned(), "one\n".to_owned())], "tracked");
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let (shell, _, window) = mount(&mut cx, &tokio, &base);
    window.simulate_resize(size(px(WIDTH_PX), px(HEIGHT_PX)));
    shell.update(window, |shell, cx| shell.open_settings(SettingsDestination::Global, cx));
    wait_until(window, "settings never opened", |window| {
        redraw(window);
        bounds(window, SETTINGS_PAGE_SELECTOR.to_owned()).is_some()
    });
    let view = bounds(window, SETTINGS_VIEW_SELECTOR.to_owned()).expect("view");
    let tree = bounds(window, SETTINGS_TREE_SELECTOR.to_owned()).expect("tree");
    let page = bounds(window, SETTINGS_PAGE_SELECTOR.to_owned()).expect("page");
    let title = bounds(window, SETTINGS_PAGE_HEADER_SELECTOR.to_owned()).expect("title");
    scroll_to_end(window, page);
    let content = bounds(window, SETTINGS_PAGE_SELECTOR.to_owned()).expect("page");
    assert!(content.top() < page.top(), "the content did not overflow and scroll: {content:?}");
    assert!(content.bottom() <= view.bottom(), "something around the page scrolls: {content:?}");
    assert_eq!(bounds(window, SETTINGS_TREE_SELECTOR.to_owned()), Some(tree), "the tree moved");
    assert_eq!(bounds(window, SETTINGS_PAGE_HEADER_SELECTOR.to_owned()), Some(title));
    assert_eq!(bounds(window, SETTINGS_VIEW_SELECTOR.to_owned()), Some(view));
}
