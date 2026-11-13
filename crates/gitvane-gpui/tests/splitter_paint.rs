use gitvane_gpui::element_ids::{
    DIFF_RESIZE_HANDLE_ID, INSPECTOR_SPLIT_HANDLE_ID, SPLIT_HANDLE_ID, split_hit_selector,
    split_line_selector,
};
use gitvane_gpui::theme;
use gpui::{Bounds, Modifiers, MouseButton, Pixels, TestAppContext, VisualTestContext, point, px};
use tokio::runtime::Runtime;

mod repository_mount;
mod support;

const DRAG_DISTANCE_PX: f32 = 40.0;
const TOLERANCE_PX: f32 = 0.5;
const SIDE_HANDLES: [&str; 2] = [SPLIT_HANDLE_ID, INSPECTOR_SPLIT_HANDLE_ID];

fn bounds_of(window: &mut VisualTestContext, selector: String) -> Bounds<Pixels> {
    support::bounds(window, selector.clone()).unwrap_or_else(|| panic!("{selector} not laid out"))
}

fn line_width(window: &mut VisualTestContext, id: &str) -> f32 {
    f32::from(bounds_of(window, split_line_selector(id)).size.width)
}

fn hit_bounds(window: &mut VisualTestContext, id: &str) -> Bounds<Pixels> {
    bounds_of(window, split_hit_selector(id))
}

fn assert_hairline(window: &mut VisualTestContext, id: &str, state: &str) {
    support::redraw(window);
    let line = line_width(window, id);
    let hit = f32::from(hit_bounds(window, id).size.width);
    assert!((line - theme::SPLIT_LINE_WIDTH_PX).abs() <= TOLERANCE_PX, "{id} {state}: {line}");
    assert!(hit > line, "{id} {state}: hit {hit} not wider than line {line}");
}

#[test]
fn the_painted_line_stays_a_hairline_at_rest_on_hover_and_while_dragging() {
    let root = tempfile::tempdir().expect("directory");
    repository_mount::manifest_fixture(root.path());
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let (window, _) = repository_mount::mount(&mut cx, &tokio, root.path());

    let mut checked = 0;
    for id in SIDE_HANDLES {
        assert_hairline(window, id, "at rest");
        let hit = hit_bounds(window, id);
        assert!((f32::from(hit.size.width) - theme::ISLAND_GAP_PX).abs() <= TOLERANCE_PX);
        window.simulate_mouse_move(hit.center(), None::<MouseButton>, Modifiers::none());
        assert_hairline(window, id, "on hover");
        window.simulate_mouse_move(point(px(0.0), px(0.0)), None::<MouseButton>, Modifiers::none());
        assert_hairline(window, id, "after the pointer left");
        checked += 1;
    }
    assert_eq!(checked, SIDE_HANDLES.len());

    let line = bounds_of(window, split_hit_selector(DIFF_RESIZE_HANDLE_ID));
    assert!(
        (f32::from(line.size.height) - theme::SPLIT_HANDLE_WIDTH_PX).abs() <= TOLERANCE_PX,
        "diff handle hit height {}",
        line.size.height
    );
    let painted =
        f32::from(bounds_of(window, split_line_selector(DIFF_RESIZE_HANDLE_ID)).size.height);
    assert!((painted - theme::SPLIT_LINE_WIDTH_PX).abs() <= TOLERANCE_PX, "{painted}");

    let sidebar = hit_bounds(window, SPLIT_HANDLE_ID);
    window.simulate_mouse_down(sidebar.center(), MouseButton::Left, Modifiers::none());
    let target = point(sidebar.center().x + px(DRAG_DISTANCE_PX), sidebar.center().y);
    window.simulate_mouse_move(target, MouseButton::Left, Modifiers::none());
    support::redraw(window);
    assert_hairline(window, SPLIT_HANDLE_ID, "while dragging");
    let dragged = hit_bounds(window, SPLIT_HANDLE_ID);
    assert!(dragged.left() > sidebar.left(), "the drag never moved the sidebar edge");
    window.simulate_mouse_up(target, MouseButton::Left, Modifiers::none());
    let released = hit_bounds(window, SPLIT_HANDLE_ID);
    window.simulate_mouse_move(
        point(target.x + px(DRAG_DISTANCE_PX), target.y),
        None::<MouseButton>,
        Modifiers::none(),
    );
    support::redraw(window);
    assert_eq!(hit_bounds(window, SPLIT_HANDLE_ID).left(), released.left());
    assert_hairline(window, SPLIT_HANDLE_ID, "after the drag");
}
