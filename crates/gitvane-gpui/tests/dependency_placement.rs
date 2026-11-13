use gitvane_gpui::element_ids::{
    CENTRE_BAR_SELECTOR, DEPENDENCY_BANNER_SELECTOR, DIFF_LIST_SELECTOR, DIFF_RESIZE_HANDLE_ID,
    GRAPH_HEADER_SELECTOR, REPOSITORY_CENTRE_SELECTOR, REPOSITORY_SUBVIEW_ID,
    dependency_row_selector, detail_file_selector, split_hit_selector,
};
use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext, point, px};
use subview_population::subviews;
use tokio::runtime::Runtime;

mod click_support;
mod git_fixture;
mod repository_mount;
mod subview_population;
mod support;

const MANIFESTS: usize = 6;
const MANIFEST_NAME: &str = "Cargo.toml";
const NOTES_PATH: &str = "z-notes.txt";
const COMMIT_MESSAGE: &str = "add manifests";
const DRAG_PAST_MINIMUM_PX: f32 = 2000.0;

fn manifest_path(index: usize) -> String {
    format!("m{index}/{MANIFEST_NAME}")
}

fn manifest_body(index: usize) -> String {
    format!(
        "[package]\nname = \"fixture{index}\"\nversion = \"0.1.0\"\n\n[dependencies]\nserde = \"1\"\n"
    )
}

fn fixture() -> (tempfile::TempDir, Runtime) {
    let root = tempfile::tempdir().expect("directory");
    let repository = repository_mount::init_repository(root.path());
    let mut files: Vec<(String, String)> =
        (0..MANIFESTS).map(|index| (manifest_path(index), manifest_body(index))).collect();
    files.push((NOTES_PATH.to_owned(), "notes\n".to_owned()));
    repository_mount::commit_files(&repository, &files, COMMIT_MESSAGE);
    (root, Runtime::new().expect("tokio runtime"))
}

fn present(window: &mut VisualTestContext, selector: String) -> bool {
    support::bounds(window, selector).is_some()
}

fn visible_rows(window: &mut VisualTestContext) -> Vec<String> {
    (0..MANIFESTS)
        .map(manifest_path)
        .filter(|path| present(window, dependency_row_selector(path)))
        .collect()
}

#[test]
fn the_strip_shows_only_the_selected_manifest_inside_the_diff_pane() {
    let (root, tokio) = fixture();
    let mut cx = TestAppContext::single();
    let (shell, _, window) = repository_mount::mount(&mut cx, &tokio, root.path());
    let view = shell
        .read_with(&*window, |shell, _| shell.repository_view().cloned())
        .expect("repository view");
    let reference = view
        .read_with(&*window, |view, _| view.palette_refs().into_iter().next())
        .expect("a reference");
    view.update(window, |view, cx| view.select(&reference.id, cx));
    repository_mount::wait_until(window, "the changed files never listed", |window| {
        present(window, detail_file_selector(MANIFESTS))
    });
    assert!(!present(window, detail_file_selector(MANIFESTS + 1)));

    let mut seen = Vec::new();
    for index in 0..MANIFESTS {
        click_support::click(window, detail_file_selector(index));
        let expected = manifest_path(index);
        repository_mount::wait_until(
            window,
            "the selected manifest row never appeared",
            |window| present(window, dependency_row_selector(&expected)),
        );
        assert_eq!(
            visible_rows(window),
            std::slice::from_ref(&expected),
            "strip rows for index {index}"
        );
        seen.push(expected);
    }
    assert_eq!(seen.len(), MANIFESTS);

    click_support::click(window, detail_file_selector(MANIFESTS));
    repository_mount::wait_until(window, "the strip never cleared", |window| {
        !present(window, DEPENDENCY_BANNER_SELECTOR.to_owned())
    });
    assert!(visible_rows(window).is_empty());

    click_support::click(window, detail_file_selector(0));
    repository_mount::wait_until(window, "the strip never returned", |window| {
        present(window, DEPENDENCY_BANNER_SELECTOR.to_owned())
    });
    let handle =
        support::bounds(window, split_hit_selector(DIFF_RESIZE_HANDLE_ID)).expect("handle");
    let centre = support::bounds(window, REPOSITORY_CENTRE_SELECTOR.to_owned()).expect("centre");
    let banner = support::bounds(window, DEPENDENCY_BANNER_SELECTOR.to_owned()).expect("banner");
    assert!(banner.top() >= handle.bottom(), "the strip sits inside the diff pane");
    assert!(banner.bottom() <= centre.bottom());

    let bar = support::bounds(window, CENTRE_BAR_SELECTOR.to_owned()).expect("bar");
    let header = support::bounds(window, GRAPH_HEADER_SELECTOR.to_owned()).expect("graph header");
    assert_eq!(header.top(), bar.bottom(), "the history body starts directly under the bar");

    repository_mount::wait_until(window, "the diff never rendered", |window| {
        present(window, DIFF_LIST_SELECTOR.to_owned())
    });
    let start = handle.center();
    window.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
    let target = point(start.x, start.y + px(DRAG_PAST_MINIMUM_PX));
    window.simulate_mouse_move(target, MouseButton::Left, Modifiers::none());
    support::redraw(window);
    window.simulate_mouse_up(target, MouseButton::Left, Modifiers::none());
    support::redraw(window);
    let shrunk =
        support::bounds(window, split_hit_selector(DIFF_RESIZE_HANDLE_ID)).expect("handle");
    assert!(shrunk.top() > handle.top(), "the drag never shrank the diff pane");
    let list = support::bounds(window, DIFF_LIST_SELECTOR.to_owned()).expect("diff list");
    let banner = support::bounds(window, DEPENDENCY_BANNER_SELECTOR.to_owned()).expect("banner");
    assert!(list.size.height > px(0.0), "the diff body collapsed at the minimum pane height");
    assert!(banner.bottom() <= centre.bottom());
}

#[test]
fn no_other_subview_shows_the_strip() {
    let (root, tokio) = fixture();
    let mut cx = TestAppContext::single();
    let (shell, _, window) = repository_mount::mount(&mut cx, &tokio, root.path());
    let view = shell
        .read_with(&*window, |shell, _| shell.repository_view().cloned())
        .expect("repository view");
    let reference = view
        .read_with(&*window, |view, _| view.palette_refs().into_iter().next())
        .expect("a reference");
    view.update(window, |view, cx| view.select(&reference.id, cx));
    repository_mount::wait_until(window, "the changed files never listed", |window| {
        present(window, detail_file_selector(MANIFESTS))
    });
    click_support::click(window, detail_file_selector(0));
    repository_mount::wait_until(window, "the strip never appeared", |window| {
        present(window, DEPENDENCY_BANNER_SELECTOR.to_owned())
    });
    let population = subviews();
    let mut inspected = 0;
    for (subview, _) in population {
        view.update(window, |view, cx| view.show_subview(subview, cx));
        repository_mount::wait_until(window, "the subview never mounted", |window| {
            present(window, REPOSITORY_SUBVIEW_ID.to_owned())
        });
        assert!(
            !present(window, DEPENDENCY_BANNER_SELECTOR.to_owned()),
            "{subview:?} shows the dependency strip"
        );
        inspected += 1;
    }
    assert_eq!(inspected, population.len());
}
