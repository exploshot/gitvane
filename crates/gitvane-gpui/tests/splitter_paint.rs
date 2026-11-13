use gitvane_gpui::element_ids::{
    DIFF_RESIZE_HANDLE_ID, INSPECTOR_SPLIT_HANDLE_ID, SPLIT_HANDLE_ID,
    graph_column_handle_selector, split_hit_selector, split_line_selector,
};
use gitvane_gpui::model::GraphColumn;
use gitvane_gpui::theme;
use gpui::{
    Bounds, Hsla, Modifiers, MouseButton, Pixels, TestAppContext, VisualTestContext, point, px, rgb,
};
use tokio::runtime::Runtime;

mod repository_mount;
mod support;

const VUE_GC_SIZE_2_PX: f32 = 2.0;
const VUE_GC_SIZE_11_PX: f32 = 11.0;
const DRAG_DISTANCE_PX: f32 = 40.0;
const TOLERANCE_PX: f32 = 0.5;
const QUAD_TOLERANCE: f32 = 1.5;
const FIXED_HANDLES: usize = 3;
const FIXTURE_FILE: &str = "a.txt";
const COMMIT_MESSAGE: &str = "add file";

#[derive(Clone, Copy)]
enum Direction {
    Width,
    Height,
}

struct Handle {
    id: String,
    direction: Direction,
}

fn handle(id: &str, direction: Direction) -> Handle {
    Handle { id: id.to_owned(), direction }
}

fn mounted_handles(window: &mut VisualTestContext) -> Vec<Handle> {
    support::redraw(window);
    let fixed = [
        handle(SPLIT_HANDLE_ID, Direction::Width),
        handle(INSPECTOR_SPLIT_HANDLE_ID, Direction::Width),
        handle(DIFF_RESIZE_HANDLE_ID, Direction::Height),
    ];
    let columns = GraphColumn::ALL
        .map(|column| handle(&graph_column_handle_selector(column.label()), Direction::Width));
    let mut mounted = Vec::new();
    for candidate in fixed.into_iter().chain(columns) {
        if support::bounds(window, split_hit_selector(&candidate.id)).is_some() {
            mounted.push(candidate);
        }
    }
    mounted
}

fn bounds_of(window: &mut VisualTestContext, selector: String) -> Bounds<Pixels> {
    support::bounds(window, selector.clone()).unwrap_or_else(|| panic!("{selector} not laid out"))
}

fn extent(bounds: Bounds<Pixels>, direction: Direction) -> f32 {
    match direction {
        Direction::Width => f32::from(bounds.size.width),
        Direction::Height => f32::from(bounds.size.height),
    }
}

fn line_color(window: &mut VisualTestContext, id: &str) -> Hsla {
    support::redraw(window);
    let line = bounds_of(window, split_line_selector(id));
    let scale = window.update(|window, _| window.scale_factor());
    let quads = window.update(|window, _| window.painted_quads());
    let matching: Vec<_> = quads
        .iter()
        .filter(|quad| {
            let close = |scaled: f32, expected: Pixels| {
                (scaled - f32::from(expected) * scale).abs() <= QUAD_TOLERANCE
            };
            close(quad.bounds.origin.x.0, line.origin.x)
                && close(quad.bounds.origin.y.0, line.origin.y)
                && close(quad.bounds.size.width.0, line.size.width)
                && close(quad.bounds.size.height.0, line.size.height)
        })
        .collect();
    assert!(!matching.is_empty(), "{id}: no painted quad for the split line");
    matching[matching.len() - 1].background.as_solid().expect("solid split line")
}

fn assert_line(window: &mut VisualTestContext, id: &str, accent: bool, state: &str) {
    let palette = theme::palette();
    let expected = Hsla::from(rgb(if accent { palette.accent } else { palette.border }));
    assert_eq!(line_color(window, id), expected, "{id} {state}: accent expected {accent}");
}

fn move_away(window: &mut VisualTestContext) {
    window.simulate_mouse_move(point(px(0.0), px(0.0)), None::<MouseButton>, Modifiers::none());
}

#[test]
fn every_splitter_has_the_vue_metrics() {
    let root = tempfile::tempdir().expect("directory");
    let repository = repository_mount::init_repository(root.path());
    repository_mount::commit_files(
        &repository,
        &[(FIXTURE_FILE.to_owned(), "a\n".to_owned())],
        COMMIT_MESSAGE,
    );
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let (_, _, window) = repository_mount::mount(&mut cx, &tokio, root.path());
    support::redraw(window);

    let handles = mounted_handles(window);
    assert!(handles.len() > FIXED_HANDLES, "no graph column handle is mounted");
    for handle in &handles {
        let line = extent(bounds_of(window, split_line_selector(&handle.id)), handle.direction);
        let hit = extent(bounds_of(window, split_hit_selector(&handle.id)), handle.direction);
        assert!((line - VUE_GC_SIZE_2_PX).abs() <= TOLERANCE_PX, "{} line {line}", handle.id);
        assert!((hit - VUE_GC_SIZE_11_PX).abs() <= TOLERANCE_PX, "{} hit {hit}", handle.id);
    }
}

#[test]
fn the_line_is_accent_only_on_hover_and_while_dragging() {
    let root = tempfile::tempdir().expect("directory");
    let repository = repository_mount::init_repository(root.path());
    repository_mount::commit_files(
        &repository,
        &[(FIXTURE_FILE.to_owned(), "a\n".to_owned())],
        COMMIT_MESSAGE,
    );
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let (_, _, window) = repository_mount::mount(&mut cx, &tokio, root.path());

    let handles = mounted_handles(window);
    assert!(handles.len() > FIXED_HANDLES, "no graph column handle is mounted");
    for handle in &handles {
        assert_line(window, &handle.id, false, "at rest");
        let hit = bounds_of(window, split_hit_selector(&handle.id));
        window.simulate_mouse_move(hit.center(), None::<MouseButton>, Modifiers::none());
        assert_line(window, &handle.id, true, "on hover");
        move_away(window);
        assert_line(window, &handle.id, false, "after the pointer left");
    }

    let sidebar = bounds_of(window, split_hit_selector(SPLIT_HANDLE_ID));
    window.simulate_mouse_down(sidebar.center(), MouseButton::Left, Modifiers::none());
    let target = point(sidebar.center().x + px(DRAG_DISTANCE_PX), sidebar.center().y);
    window.simulate_mouse_move(target, MouseButton::Left, Modifiers::none());
    assert_line(window, SPLIT_HANDLE_ID, true, "while dragging");
    let dragged = bounds_of(window, split_hit_selector(SPLIT_HANDLE_ID));
    assert!(dragged.left() > sidebar.left(), "the drag never moved the sidebar edge");
    window.simulate_mouse_up(target, MouseButton::Left, Modifiers::none());
    move_away(window);
    assert_line(window, SPLIT_HANDLE_ID, false, "after the drag ended");
}
