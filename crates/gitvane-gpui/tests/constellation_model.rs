use gitvane_gpui::model::{
    Anchor, Constellation, DetailLevel, Rect, Viewport, hit_test, step_target,
};

const ZOOM_SAMPLES: [(f32, DetailLevel); 6] = [
    (0.2, DetailLevel::Far),
    (0.69, DetailLevel::Far),
    (0.7, DetailLevel::Mid),
    (1.49, DetailLevel::Mid),
    (1.5, DetailLevel::Near),
    (2.4, DetailLevel::Near),
];

#[test]
fn zoom_maps_to_detail_levels() {
    assert!(ZOOM_SAMPLES.len() >= 6);
    for (zoom, level) in ZOOM_SAMPLES {
        assert_eq!(DetailLevel::from_zoom(zoom), level);
    }
}

#[test]
fn canonical_zoom_round_trips() {
    let levels = [DetailLevel::Far, DetailLevel::Mid, DetailLevel::Near];
    assert_eq!(levels.len(), 3);
    for level in levels {
        assert_eq!(DetailLevel::from_zoom(level.zoom()), level);
    }
}

#[test]
fn step_order_walks_and_stops_at_ends() {
    let order = [2, 0, 1];
    assert_eq!(order.len(), 3);
    assert_eq!(step_target(&order, None, 1), Some(2));
    assert_eq!(step_target(&order, None, -1), Some(1));
    assert_eq!(step_target(&order, Some(2), 1), Some(0));
    assert_eq!(step_target(&order, Some(0), 1), Some(1));
    assert_eq!(step_target(&order, Some(1), 1), None);
    assert_eq!(step_target(&order, Some(2), -1), None);
}

#[test]
fn anchor_keeps_the_point_under_the_pointer_after_reflow() {
    let before = [Rect::new(0.0, 0.0, 100.0, 40.0), Rect::new(200.0, 0.0, 100.0, 40.0)];
    let after = [Rect::new(0.0, 0.0, 400.0, 160.0), Rect::new(500.0, 0.0, 400.0, 160.0)];
    assert_eq!(before.len(), after.len());
    let pointer = (250.0, 10.0);
    let anchor = Anchor::at(&before, pointer);
    assert_eq!(anchor.map(|anchor| anchor.node), Some(1));
    let moved = anchor.and_then(|anchor| anchor.world_point(&after));
    assert_eq!(moved, Some((700.0, 40.0)));
    let mut viewport = Viewport::new((800.0, 600.0));
    viewport.keep_under(pointer, (700.0, 40.0));
    assert_eq!(viewport.to_screen((700.0, 40.0)), pointer);
}

#[test]
fn hit_test_prefers_the_topmost_node() {
    let rects = [Rect::new(0.0, 0.0, 50.0, 50.0), Rect::new(25.0, 25.0, 50.0, 50.0)];
    assert_eq!(rects.len(), 2);
    assert_eq!(hit_test(&rects, (30.0, 30.0)), Some(1));
    assert_eq!(hit_test(&rects, (5.0, 5.0)), Some(0));
    assert_eq!(hit_test(&rects, (500.0, 5.0)), None);
}

#[test]
fn empty_analysis_builds_no_constellation() {
    assert!(Constellation::build(&[]).is_none());
}
