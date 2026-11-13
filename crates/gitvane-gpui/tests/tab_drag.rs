use gitvane_gpui::model::{
    TAB_DRAG_THRESHOLD_PX, TabDrag, TabRect, has_crossed_drag_threshold, index_for_pointer_x,
    reorder_tab_ids,
};

const TAB_WIDTH: f32 = 100.0;
const TAB_GAP: f32 = 4.0;

#[test]
fn the_drag_threshold_is_four_pixels_on_either_axis() {
    assert_eq!(TAB_DRAG_THRESHOLD_PX, 4.0);
    assert!(!has_crossed_drag_threshold(3.9, -3.9));
    assert!(has_crossed_drag_threshold(4.0, 0.0));
    assert!(has_crossed_drag_threshold(0.0, -4.0));
    assert!(has_crossed_drag_threshold(-5.0, 0.0));
}

fn rects(count: usize) -> Vec<TabRect<usize>> {
    (0..count)
        .map(|key| TabRect { key, left: key as f32 * (TAB_WIDTH + TAB_GAP), width: TAB_WIDTH })
        .collect()
}

#[test]
fn the_pointer_index_counts_the_other_tabs_whose_midpoint_it_passed() {
    let rects = rects(3);
    assert_eq!(rects.len(), 3);
    assert_eq!(index_for_pointer_x(&rects, &0, 0.0), 0);
    assert_eq!(index_for_pointer_x(&rects, &0, 160.0), 1);
    assert_eq!(index_for_pointer_x(&rects, &0, 500.0), 2);
    assert_eq!(index_for_pointer_x(&rects, &2, 0.0), 0);
    assert_eq!(index_for_pointer_x(&rects, &1, 54.0), 1);
    assert_eq!(index_for_pointer_x(&rects, &1, 50.0), 0);
}

#[test]
fn reordering_moves_the_id_and_clamps_the_target() {
    let order = vec!["a", "b", "c"];
    assert_eq!(reorder_tab_ids(&order, &"a", 2), ["b", "c", "a"]);
    assert_eq!(reorder_tab_ids(&order, &"c", 0), ["c", "a", "b"]);
    assert_eq!(reorder_tab_ids(&order, &"a", 99), ["b", "c", "a"]);
    assert_eq!(reorder_tab_ids(&order, &"b", 1), order);
    assert_eq!(reorder_tab_ids(&order, &"z", 0), order);
    assert!(reorder_tab_ids::<&str>(&[], &"a", 0).is_empty());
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
fn dragging_past_a_neighbour_displaces_it_by_the_dragged_width_and_gap() {
    let mut drag = TabDrag::begin(0, 10.0, 10.0, rects(3), TAB_GAP);
    let travelled = TAB_WIDTH + 10.0;
    drag.pointer_moved(10.0 + travelled, 10.0);
    assert!(drag.is_active());
    assert_eq!(drag.order(), [1, 0, 2]);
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
    assert_eq!(drag.order(), [1, 2, 0]);
}

#[test]
fn dragging_back_to_the_origin_slot_yields_the_original_order() {
    let mut drag = TabDrag::begin(1, 0.0, 0.0, rects(3), TAB_GAP);
    drag.pointer_moved(200.0, 0.0);
    assert_eq!(drag.order(), [0, 2, 1]);
    drag.pointer_moved(0.0, 0.0);
    assert_eq!(drag.order(), [0, 1, 2]);
    assert_eq!(drag.displacement_for(&2), 0.0);
}
