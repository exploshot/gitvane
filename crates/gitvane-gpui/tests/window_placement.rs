use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gitvane_gpui::atoms::IconName;
use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::model::WindowControlAction;
use gitvane_gpui::molecules::{control_specs, decorations_for, resize_edges};
use gitvane_gpui::shortcuts::Platform;
use gitvane_gpui::window_session::resolve_placement as resolve;
use gitvane_gpui::window_session::{DisplayArea, FIRST_LAUNCH_FRACTION as F, SETTLE};
use gitvane_gpui::window_session::{WindowBoundsSaver, capture, launch_placement};
use gpui::{
    AppContext, Decorations, Entity, ResizeEdge, TestAppContext, Tiling, WindowBounds,
    WindowDecorations,
};
use shared_errors::Error;
use store::{DURABLE_RECORD_BUDGET_BYTES, SavedWindowBounds, SqlStore, WindowMode, WindowRect};
use store::{get_window_bounds, open_app_sql_store, put_window_bounds};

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
fn saved_bounds_are_restored_on_their_display_clamped_or_moved_and_first_launch_is_centred() {
    let a = display("a", rect(0.0, 25.0, 1280.0, 775.0));
    let b = display("b", rect(f32::NAN, 0.0, 1920.0, 1080.0));
    let unusable = display("a", rect(0.0, 0.0, 0.0, 775.0));
    let displays = [a.clone(), b, display("c", rect(1280.0, 0.0, 2560.0, 1400.0))];
    let on_c = saved(rect(2000.0, 100.0, 1000.0, 700.0), WindowMode::Fullscreen, "c");
    for primary in [&a, &unusable] {
        assert_eq!(resolve(Some(&on_c), &displays, primary), Some(on_c.clone()));
    }
    for (id, from, to) in [
        ("a", rect(5000.0, -300.0, 1000.0, 700.0), rect(280.0, 25.0, 1000.0, 700.0)),
        ("a", rect(-50.0, 0.0, 4000.0, 3000.0), a.visible),
        ("gone", rect(3000.0, 200.0, 1000.0, 700.0), rect(280.0, 100.0, 1000.0, 700.0)),
        ("b", rect(3000.0, 200.0, 1000.0, 700.0), rect(280.0, 100.0, 1000.0, 700.0)),
    ] {
        let resolved = resolve(Some(&saved(from, WindowMode::Windowed, id)), &displays, &a);
        assert_eq!(resolved, Some(saved(to, WindowMode::Windowed, "a")));
    }
    let (width, height) = (1280.0 * F, 775.0 * F);
    let centred = rect((1280.0 - width) / 2.0, 25.0 + (775.0 - height) / 2.0, width, height);
    assert_eq!(resolve(None, &[], &a), Some(saved(centred, WindowMode::Maximized, "a")));
    assert_eq!(resolve(None, &displays, &unusable), None);
}

#[test]
fn the_test_platform_launches_first_then_clamps_and_captures_the_window() {
    let mut cx = TestAppContext::single();
    let first = cx.update(|cx| launch_placement(None, cx)).expect("a primary display");
    let (WindowBounds::Maximized(bounds), Some(_)) = first else { panic!("first launch") };
    assert_eq!(bounds.size.width.as_f32(), 1920.0 * F);
    let stored = saved(rect(9000.0, 9000.0, 800.0, 600.0), WindowMode::Fullscreen, "gone");
    let restored = cx.update(|cx| launch_placement(Some(&stored), cx)).expect("a primary display");
    let (WindowBounds::Fullscreen(bounds), _) = restored else { panic!("fullscreen restored") };
    assert_eq!((bounds.origin.x.as_f32(), bounds.origin.y.as_f32()), (1120.0, 480.0));
    let captured = cx.add_empty_window().update(|window, cx| capture(window, cx));
    assert_eq!(captured.mode, WindowMode::Windowed);
    assert!(captured.display_id.is_some() && captured.rect.is_usable());
}

type Harness = (TestAppContext, Arc<SqlStore>, Entity<WindowBoundsSaver>, Entity<MessageCentre>);

fn harness(directory: &tempfile::TempDir, restore: Option<WindowRect>) -> Harness {
    let mut cx = TestAppContext::single();
    let store = Arc::new(open_app_sql_store(directory.path()).expect("store"));
    let messages = cx.new(|_| MessageCentre::new());
    let saver = cx.new(|_| WindowBoundsSaver::new(Arc::clone(&store), messages.clone(), restore));
    (cx, store, saver, messages)
}

fn windowed(width: f32) -> SavedWindowBounds {
    saved(rect(0.0, 0.0, width, 600.0), WindowMode::Windowed, "a")
}

fn record(h: &mut Harness, bounds: SavedWindowBounds, then_advance: Duration) -> &mut Harness {
    h.2.update(&mut h.0, |saver, cx| saver.record(bounds, cx));
    advance(h, then_advance)
}

fn advance(h: &mut Harness, by: Duration) -> &mut Harness {
    h.0.executor().advance_clock(by);
    h.0.run_until_parked();
    h
}

fn flush(h: &mut Harness) -> Result<Option<SavedWindowBounds>, Error> {
    let flush = h.2.update(&mut h.0, |saver, cx| saver.write_unwritten(cx));
    let outcome = Rc::new(RefCell::new(None));
    let sink = Rc::clone(&outcome);
    h.0.spawn(async move |_| *sink.borrow_mut() = Some(flush.await)).detach();
    h.0.run_until_parked();
    outcome.take().expect("write_unwritten task did not settle")?;
    Ok(get_window_bounds(&h.1).expect("read"))
}

#[test]
fn settle_restarts_per_event_quit_flush_writes_only_unwritten_and_failures_reach_messages() {
    let directory = tempfile::tempdir().expect("tempdir");
    let h = &mut harness(&directory, None);
    record(record(h, windowed(800.0), SETTLE / 2), windowed(900.0), SETTLE / 2);
    assert_eq!(get_window_bounds(&h.1).expect("read"), None);
    assert_eq!(get_window_bounds(&advance(h, SETTLE).1).expect("read"), Some(windowed(900.0)));
    assert_eq!(flush(record(h, windowed(700.0), SETTLE / 2)).ok(), Some(Some(windowed(700.0))));
    put_window_bounds(&h.1, &windowed(950.0)).expect("write");
    assert_eq!(flush(advance(h, SETTLE)).ok(), Some(Some(windowed(950.0))));
    let mut oversized = windowed(800.0);
    oversized.display_id = Some("x".repeat(DURABLE_RECORD_BUDGET_BYTES));
    record(h, oversized.clone(), SETTLE);
    assert_eq!(h.3.read_with(&h.0, |messages, _| messages.entries().len()), 1);
    assert!(matches!(flush(h), Err(Error::Store { .. })));
    record(h, windowed(300.0), SETTLE);
    assert_eq!(flush(h).ok(), Some(Some(windowed(300.0))));
}

#[test]
fn repeated_save_failures_share_one_keyed_message() {
    let directory = tempfile::tempdir().expect("tempdir");
    let h = &mut harness(&directory, None);
    let mut oversized = windowed(800.0);
    oversized.display_id = Some("x".repeat(DURABLE_RECORD_BUDGET_BYTES));
    for _ in 0..3 {
        record(h, oversized.clone(), SETTLE);
    }
    assert_eq!(h.3.read_with(&h.0, |messages, _| messages.entries().len()), 1);
}

#[test]
fn maximized_windows_persist_the_restore_rect_not_the_zoomed_frame() {
    let directory = tempfile::tempdir().expect("tempdir");
    let zoomed = rect(0.0, 25.0, 1920.0, 1055.0);
    let h = &mut harness(&directory, None);
    record(h, windowed(800.0), SETTLE);
    record(h, saved(zoomed, WindowMode::Maximized, "a"), SETTLE);
    let expected = saved(windowed(800.0).rect, WindowMode::Maximized, "a");
    assert_eq!(get_window_bounds(&h.1).expect("read"), Some(expected));
    let seeded = rect(40.0, 60.0, 900.0, 650.0);
    let relaunch = tempfile::tempdir().expect("tempdir");
    let h = &mut harness(&relaunch, Some(seeded));
    record(h, saved(zoomed, WindowMode::Maximized, "a"), SETTLE);
    let expected = saved(seeded, WindowMode::Maximized, "a");
    assert_eq!(get_window_bounds(&h.1).expect("read"), Some(expected));
}

const CLIENT_DECORATIONS: Decorations =
    Decorations::Client { tiling: Tiling { top: false, left: false, right: false, bottom: false } };
const CONTROL_COUNT: usize = 3;
const EDGE_AND_CORNER_COUNT: usize = 8;

#[test]
fn linux_requests_client_decorations_and_macos_keeps_the_default() {
    assert_eq!(decorations_for(Platform::Other), Some(WindowDecorations::Client));
    assert_eq!(decorations_for(Platform::Mac), None);
}

#[test]
fn client_decorations_show_three_distinct_controls_and_server_decorations_none() {
    for maximized in [false, true] {
        let shown = control_specs(CLIENT_DECORATIONS, maximized);
        assert_eq!(shown.len(), CONTROL_COUNT);
        let icons: HashSet<IconName> = shown.iter().map(|spec| spec.icon).collect();
        let ids: HashSet<&str> = shown.iter().map(|spec| spec.id).collect();
        assert_eq!(icons.len(), shown.len(), "{maximized}");
        assert_eq!(ids.len(), shown.len(), "{maximized}");
        assert!(control_specs(Decorations::Server, maximized).is_empty());
    }
}

#[test]
fn the_maximize_control_becomes_restore_when_maximized() {
    let maximize_icon = |maximized| {
        control_specs(CLIENT_DECORATIONS, maximized)
            .into_iter()
            .find(|spec| spec.action == WindowControlAction::ToggleMaximize)
            .map(|spec| spec.icon)
    };
    assert_eq!(maximize_icon(false), Some(IconName::Square));
    assert_eq!(maximize_icon(true), Some(IconName::Copy));
    let minimize = control_specs(CLIENT_DECORATIONS, false)
        .into_iter()
        .find(|spec| spec.action == WindowControlAction::Minimize)
        .map(|spec| spec.icon);
    assert_eq!(minimize, Some(IconName::Minus));
}

#[test]
fn resize_edges_cover_the_untiled_client_frame_only() {
    let all = resize_edges(CLIENT_DECORATIONS, false);
    assert_eq!(all.len(), EDGE_AND_CORNER_COUNT);
    assert!(resize_edges(Decorations::Server, false).is_empty());
    assert!(resize_edges(CLIENT_DECORATIONS, true).is_empty());
    let left_tiled = Decorations::Client { tiling: Tiling { left: true, ..Tiling::default() } };
    let remaining = resize_edges(left_tiled, false);
    assert_eq!(remaining.len(), EDGE_AND_CORNER_COUNT - 3);
    let left_side = [ResizeEdge::Left, ResizeEdge::TopLeft, ResizeEdge::BottomLeft];
    assert!(remaining.iter().all(|edge| !left_side.contains(edge)));
}
