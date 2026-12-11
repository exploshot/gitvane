use gitvane_gpui::model::{TAB_DRAG_THRESHOLD_PX, TabDrag, TabRect};

const TAB_WIDTH: f32 = 100.0;
const TAB_GAP: f32 = 4.0;

fn rects(count: usize) -> Vec<TabRect<usize>> {
    (0..count)
        .map(|key| TabRect { key, left: key as f32 * (TAB_WIDTH + TAB_GAP), width: TAB_WIDTH })
        .collect()
}

fn dropped_index(start: usize, pointer_x: f32) -> usize {
    let mut drag = TabDrag::begin(start, 0.0, 0.0, rects(3), TAB_GAP);
    drag.pointer_moved(pointer_x, 0.0);
    drag.finish().expect("drop").to_index
}

#[test]
fn the_drop_index_counts_the_other_tabs_whose_midpoint_the_dragged_centre_passed() {
    assert_eq!(dropped_index(0, 160.0), 1);
    assert_eq!(dropped_index(0, 500.0), 2);
    assert_eq!(dropped_index(2, -500.0), 0);
    assert_eq!(dropped_index(1, 4.0), 1);
    assert_eq!(dropped_index(1, -110.0), 0);
}

#[test]
fn a_drag_below_the_threshold_neither_displaces_nor_drops() {
    let mut drag = TabDrag::begin(0, 10.0, 10.0, rects(3), TAB_GAP);
    drag.pointer_moved(13.0, 12.0);
    assert!(!drag.is_active());
    assert_eq!(drag.displacement_for(&0), 0.0);
    assert_eq!(drag.displacement_for(&1), 0.0);
    assert_eq!(drag.finish(), None);
}

#[test]
fn a_move_of_exactly_the_threshold_on_either_axis_starts_the_drag() {
    for (dx, dy) in [(TAB_DRAG_THRESHOLD_PX, 0.0), (0.0, -TAB_DRAG_THRESHOLD_PX)] {
        let mut drag = TabDrag::begin(0, 0.0, 0.0, rects(3), TAB_GAP);
        drag.pointer_moved(dx, dy);
        assert!(drag.is_active(), "{dx} {dy}");
    }
}

#[test]
fn dragging_past_a_neighbour_displaces_it_by_the_dragged_width_and_gap() {
    let mut drag = TabDrag::begin(0, 10.0, 10.0, rects(3), TAB_GAP);
    let travelled = TAB_WIDTH + 10.0;
    drag.pointer_moved(10.0 + travelled, 10.0);
    assert!(drag.is_active());
    assert_eq!(drag.displacement_for(&0), travelled);
    assert_eq!(drag.displacement_for(&1), -(TAB_WIDTH + TAB_GAP));
    assert_eq!(drag.displacement_for(&2), 0.0);
    let drop = drag.finish().expect("drop");
    assert_eq!((drop.id, drop.to_index), (0, 1));
}

#[test]
fn the_dragged_tab_is_clamped_to_the_strip() {
    let mut drag = TabDrag::begin(0, 0.0, 0.0, rects(3), TAB_GAP);
    drag.pointer_moved(-500.0, 0.0);
    assert_eq!(drag.displacement_for(&0), 0.0);
    drag.pointer_moved(5000.0, 0.0);
    assert_eq!(drag.displacement_for(&0), 2.0 * (TAB_WIDTH + TAB_GAP));
    assert_eq!(drag.finish().expect("drop").to_index, 2);
}

#[test]
fn dragging_back_to_the_origin_slot_yields_the_original_order() {
    let mut drag = TabDrag::begin(1, 0.0, 0.0, rects(3), TAB_GAP);
    drag.pointer_moved(200.0, 0.0);
    assert_eq!(drag.displacement_for(&2), -(TAB_WIDTH + TAB_GAP));
    drag.pointer_moved(0.0, 0.0);
    assert_eq!(drag.displacement_for(&2), 0.0);
    assert_eq!(drag.finish().expect("drop").to_index, 1);
}

#[test]
fn a_cancelled_drag_stays_active_for_the_release_but_neither_displaces_nor_drops() {
    let mut drag = TabDrag::begin(0, 0.0, 0.0, rects(3), TAB_GAP);
    drag.pointer_moved(TAB_WIDTH + 10.0, 0.0);
    assert_eq!(drag.displacement_for(&1), -(TAB_WIDTH + TAB_GAP));
    drag.cancel();
    assert!(drag.owns_pointer());
    drag.pointer_moved(2.0 * TAB_WIDTH, 0.0);
    for key in 0..3 {
        assert_eq!(drag.displacement_for(&key), 0.0);
    }
    assert_eq!(drag.finish(), None);
}
