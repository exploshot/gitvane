use gitvane_gpui::window_placement::{
    DisplayArea, FIRST_LAUNCH_VISIBLE_FRACTION, resolve_placement,
};
use gitvane_gpui::window_session::{capture, launch_placement};
use gpui::{TestAppContext, WindowBounds};
use store::{SavedWindowBounds, WindowMode, WindowRect};

fn place(
    saved: Option<&SavedWindowBounds>,
    displays: &[DisplayArea],
    primary: &DisplayArea,
) -> SavedWindowBounds {
    resolve_placement(saved, displays, primary).expect("usable primary display")
}

fn rect(x: f32, y: f32, width: f32, height: f32) -> WindowRect {
    WindowRect { x, y, width, height }
}

fn display(id: &str, visible: WindowRect) -> DisplayArea {
    DisplayArea { id: Some(id.to_owned()), visible }
}

fn saved(rect: WindowRect, mode: WindowMode, display_id: &str) -> SavedWindowBounds {
    SavedWindowBounds { rect, mode, display_id: Some(display_id.to_owned()) }
}

#[test]
fn saved_bounds_on_a_present_display_are_restored_unchanged() {
    let primary = display("a", rect(0.0, 0.0, 1920.0, 1055.0));
    let second = display("b", rect(1920.0, 0.0, 2560.0, 1400.0));
    let displays = [primary.clone(), second];
    let stored = saved(rect(2000.0, 100.0, 1000.0, 700.0), WindowMode::Windowed, "b");
    let resolved = place(Some(&stored), &displays, &primary);
    assert_eq!(resolved, stored);
}

#[test]
fn maximised_and_fullscreen_modes_survive_restore() {
    let primary = display("a", rect(0.0, 0.0, 1920.0, 1055.0));
    let displays = [primary.clone()];
    let modes = [WindowMode::Maximized, WindowMode::Fullscreen];
    for mode in modes {
        let stored = saved(rect(100.0, 100.0, 800.0, 600.0), mode, "a");
        assert_eq!(place(Some(&stored), &displays, &primary).mode, mode);
    }
}

#[test]
fn bounds_off_screen_on_a_present_display_are_clamped_inside_it() {
    let primary = display("a", rect(0.0, 25.0, 1920.0, 1030.0));
    let displays = [primary.clone()];
    let stored = saved(rect(5000.0, -300.0, 1000.0, 700.0), WindowMode::Windowed, "a");
    let resolved = place(Some(&stored), &displays, &primary);
    assert_eq!(resolved.rect, rect(920.0, 25.0, 1000.0, 700.0));
}

#[test]
fn oversized_bounds_shrink_to_the_visible_area() {
    let primary = display("a", rect(0.0, 25.0, 1280.0, 775.0));
    let displays = [primary.clone()];
    let stored = saved(rect(-50.0, 0.0, 4000.0, 3000.0), WindowMode::Windowed, "a");
    let resolved = place(Some(&stored), &displays, &primary);
    assert_eq!(resolved.rect, primary.visible);
}

#[test]
fn a_missing_display_falls_back_to_the_primary_visible_area() {
    let primary = display("a", rect(0.0, 25.0, 1920.0, 1030.0));
    let displays = [primary.clone()];
    let stored = saved(rect(3000.0, 200.0, 1000.0, 700.0), WindowMode::Windowed, "gone");
    let resolved = place(Some(&stored), &displays, &primary);
    assert_eq!(resolved.display_id.as_deref(), Some("a"));
    assert_eq!(resolved.rect, rect(920.0, 200.0, 1000.0, 700.0));
}

#[test]
fn first_launch_is_maximised_with_a_default_derived_from_the_display() {
    let primary = display("a", rect(0.0, 25.0, 2000.0, 1000.0));
    let resolved = place(None, &[primary.clone()], &primary);
    let width = 2000.0 * FIRST_LAUNCH_VISIBLE_FRACTION;
    let height = 1000.0 * FIRST_LAUNCH_VISIBLE_FRACTION;
    assert_eq!(resolved.mode, WindowMode::Maximized);
    assert_eq!(resolved.display_id.as_deref(), Some("a"));
    assert_eq!(resolved.rect.width, width);
    assert_eq!(resolved.rect.height, height);
    assert_eq!(resolved.rect.x, (2000.0 - width) / 2.0);
    assert_eq!(resolved.rect.y, 25.0 + (1000.0 - height) / 2.0);
}

#[test]
fn unusable_saved_bounds_read_as_nothing_saved() {
    let primary = display("a", rect(0.0, 0.0, 1920.0, 1080.0));
    let first = place(None, &[primary.clone()], &primary);
    let broken = [
        rect(f32::NAN, 0.0, 800.0, 600.0),
        rect(0.0, 0.0, 0.0, 600.0),
        rect(0.0, 0.0, 800.0, -1.0),
        rect(f32::INFINITY, 0.0, 800.0, 600.0),
    ];
    for rect in broken {
        let stored = saved(rect, WindowMode::Windowed, "a");
        assert_eq!(place(Some(&stored), &[primary.clone()], &primary), first);
    }
}

#[test]
fn an_unusable_primary_display_resolves_to_no_placement() {
    let broken = display("a", rect(0.0, 0.0, 0.0, 1080.0));
    let nan = display("b", rect(f32::NAN, 0.0, 1920.0, 1080.0));
    assert!(resolve_placement(None, &[broken.clone()], &broken).is_none());
    assert!(resolve_placement(None, &[nan.clone()], &nan).is_none());
}

#[test]
fn an_unusable_saved_display_falls_back_to_the_primary() {
    let primary = display("a", rect(0.0, 0.0, 1920.0, 1080.0));
    let broken = display("b", rect(f32::NAN, 0.0, 1920.0, 1080.0));
    let stored = saved(rect(100.0, 100.0, 800.0, 600.0), WindowMode::Windowed, "b");
    let resolved = place(Some(&stored), &[primary.clone(), broken], &primary);
    assert_eq!(resolved.display_id.as_deref(), Some("a"));
    assert_eq!(resolved.rect, stored.rect);
}

#[test]
fn launch_placement_opens_the_first_launch_default_on_the_test_display() {
    let mut cx = TestAppContext::single();
    let placement = cx.update(|cx| launch_placement(None, cx)).expect("a primary display");
    let WindowBounds::Maximized(bounds) = placement.bounds else {
        panic!("first launch must be maximised");
    };
    assert_eq!(bounds.size.width.as_f32(), 1920.0 * FIRST_LAUNCH_VISIBLE_FRACTION);
    assert!(placement.display_id.is_some());
}

#[test]
fn launch_placement_restores_the_saved_mode_and_clamps() {
    let mut cx = TestAppContext::single();
    let stored = SavedWindowBounds {
        rect: rect(9000.0, 9000.0, 800.0, 600.0),
        mode: WindowMode::Fullscreen,
        display_id: None,
    };
    let placement = cx.update(|cx| launch_placement(Some(&stored), cx)).expect("a primary display");
    let WindowBounds::Fullscreen(bounds) = placement.bounds else {
        panic!("saved fullscreen must restore as fullscreen");
    };
    assert_eq!(bounds.origin.x.as_f32(), 1920.0 - 800.0);
    assert_eq!(bounds.origin.y.as_f32(), 1080.0 - 600.0);
}

#[test]
fn capture_reports_the_windowed_bounds_and_display() {
    let mut cx = TestAppContext::single();
    let window = cx.add_empty_window();
    let captured = window.update(|window, cx| capture(window, cx));
    assert_eq!(captured.mode, WindowMode::Windowed);
    assert!(captured.display_id.is_some());
    assert!(captured.rect.width > 0.0 && captured.rect.height > 0.0);
}
